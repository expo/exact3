//! Generates `format.json` body-contract and per-opcode verification metadata
//! (`BodyKind`, `ResultArity`, `OperandScope`, `StackEffect`, `LocalsEffect`,
//! `CodeSite`, `Opcode::*`, and `Plan::each_code_site`) from `tables/format.json`
//! (LLP 1228.000 D2).

use super::{parse_codec, pascal, Codec, Schema, LENT_TABLES};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

fn import_kinds_from_schema(schema: &Schema) -> Vec<String> {
    schema
        .enums
        .get("ImportKind")
        .expect("format: missing `ImportKind` enum")
        .iter()
        .map(|v| pascal(v))
        .collect()
}

fn validate_ref_scope(
    owner: &str,
    field: &str,
    scope: &str,
    codec: &Codec,
    table_scopes: &BTreeMap<&str, &str>,
    import_kinds: &[String],
) {
    if scope == "vocab" || scope == "literal" {
        assert!(
            !matches!(
                codec,
                Codec::Str
                    | Codec::OptStr
                    | Codec::Bytes
                    | Codec::Code
                    | Codec::Idx(_)
                    | Codec::Opt(_)
                    | Codec::Range(_)
            ),
            "format: `{owner}.{field}` has reference codec and cannot use ref_scope `{scope}`"
        );
        return;
    }
    if scope == "root_only" {
        assert!(
            matches!(codec, Codec::Opt(t) if table_scopes.get(t.as_str()) == Some(&"root_global")),
            "format: `{owner}.{field}` ref_scope `root_only` requires `opt:<root_global>`"
        );
        return;
    }
    if let Some(target) = scope
        .strip_prefix("def_local(")
        .and_then(|s| s.strip_suffix(')'))
    {
        if target == "code" {
            assert!(
                matches!(codec, Codec::Code),
                "format: `{owner}.{field}` ref_scope `def_local(code)` requires `code` codec"
            );
            return;
        }
        if target == "view" {
            assert!(
                owner == "view" && matches!(codec, Codec::U32),
                "format: `{owner}.{field}` ref_scope `def_local(view)` is valid only on `view` u32 fields"
            );
            return;
        }
        assert_eq!(
            table_scopes.get(target).copied(),
            Some("def_sliced"),
            "format: `{owner}.{field}` ref_scope `def_local({target})` MUST target a `def_sliced` table (P15)"
        );
        match codec {
            Codec::Idx(t) | Codec::Opt(t) | Codec::Range(t) => assert_eq!(
                t, target,
                "format: `{owner}.{field}` codec table `{t}` disagrees with `def_local({target})`"
            ),
            Codec::U16
                if (owner == "CollectionWrite" && target == "collection_writes")
                    || (owner == "Emit" && target == "actions") => {}
            _ => panic!(
                "format: `{owner}.{field}` ref_scope `def_local({target})` requires idx/opt/range codec"
            ),
        }
        return;
    }
    if let Some(kind) = scope
        .strip_prefix("import(")
        .and_then(|s| s.strip_suffix(')'))
    {
        assert!(
            import_kinds.iter().any(|k| k == kind),
            "format: `{owner}.{field}` unknown ImportKind `{kind}` in `{scope}`"
        );
        match codec {
            Codec::Str | Codec::OptStr => assert_eq!(kind, "Str"),
            Codec::Bytes => assert_eq!(kind, "Data"),
            Codec::U32 if kind == "SessionSlot" => {}
            Codec::Idx(t) | Codec::Opt(t) | Codec::Range(t) => assert_eq!(
                table_scopes.get(t.as_str()).copied(),
                Some("root_global"),
                "format: `{owner}.{field}` `import({kind})` must target a `root_global` table, not `{t}`"
            ),
            _ => panic!(
                "format: `{owner}.{field}` `import({kind})` requires str/bytes/idx/opt/range codec"
            ),
        }
        return;
    }
    panic!("format: `{owner}.{field}` unknown ref_scope `{scope}`");
}

pub(super) fn validate_metadata(schema: &Schema) {
    let import_kinds = import_kinds_from_schema(schema);
    let mut table_scopes: BTreeMap<&str, &str> = BTreeMap::new();
    let mut def_sliced_tables: BTreeSet<&str> = BTreeSet::new();
    for t in &schema.tables {
        assert!(
            matches!(t.scope.as_str(), "root_global" | "def_sliced"),
            "format: table `{}` invalid scope `{}`",
            t.name,
            t.scope
        );
        table_scopes.insert(t.name.as_str(), t.scope.as_str());
        if t.scope == "def_sliced" {
            def_sliced_tables.insert(t.name.as_str());
        }
    }
    // Enforce 1:1 lockstep between `def_sliced` tables and `pic_defs.<table_name>_end` columns (P15).
    let pic_defs = schema
        .tables
        .iter()
        .find(|t| t.name == "pic_defs")
        .expect("format: missing `pic_defs` table");
    let pic_fields: BTreeSet<&str> = pic_defs.fields.iter().map(|f| f.name.as_str()).collect();
    for tn in &def_sliced_tables {
        let end_col = format!("{tn}_end");
        assert!(
            pic_fields.contains(end_col.as_str()),
            "format: def_sliced table `{tn}` missing `pic_defs.{end_col}` slice end column (P15)"
        );
    }

    for t in &schema.tables {
        for f in &t.fields {
            let codec = parse_codec(&f.codec);
            if t.scope == "def_sliced" {
                let ref_scope = f.ref_scope.as_deref().unwrap_or_else(|| {
                    panic!(
                        "format: def_sliced column `{}.{}` missing `ref_scope` (LLP 1228.002 D1.2)",
                        t.name, f.name
                    )
                });
                validate_ref_scope(
                    &t.name,
                    &f.name,
                    ref_scope,
                    &codec,
                    &table_scopes,
                    &import_kinds,
                );
            }
            let is_code = matches!(codec, Codec::Code);
            if is_code {
                let kind = f.body_kind.as_deref().unwrap_or_else(|| {
                    panic!(
                        "format: code column `{}.{}` missing `body_kind`",
                        t.name, f.name
                    )
                });
                assert!(
                    matches!(kind, "Expr" | "Turn" | "Optimistic" | "Init"),
                    "format: `{}.{}` invalid body_kind `{kind}`",
                    t.name,
                    f.name
                );
                let params = f.param_arity_source.as_deref().unwrap_or_else(|| {
                    panic!(
                        "format: code column `{}.{}` missing `param_arity_source`",
                        t.name, f.name
                    )
                });
                assert!(
                    matches!(params, "Zero" | "One" | "ActionParams" | "ResourceEach"),
                    "format: `{}.{}` invalid param_arity_source `{params}`",
                    t.name,
                    f.name
                );
                let result = f.result_arity.as_deref().unwrap_or_else(|| {
                    panic!(
                        "format: code column `{}.{}` missing `result_arity`",
                        t.name, f.name
                    )
                });
                assert!(
                    matches!(result, "Zero" | "One"),
                    "format: `{}.{}` invalid result_arity `{result}`",
                    t.name,
                    f.name
                );
            } else {
                assert!(
                    f.body_kind.is_none()
                        && f.param_arity_source.is_none()
                        && f.result_arity.is_none(),
                    "format: non-code column `{}.{}` must not carry body contract keys",
                    t.name,
                    f.name
                );
            }
        }
    }
    for op in &schema.opcodes {
        assert_eq!(
            op.operand_scopes.len(),
            op.operands.len(),
            "format: opcode `{}` operand_scopes length must match operands",
            op.name
        );
        assert_eq!(
            op.ref_scopes.len(),
            op.operands.len(),
            "format: opcode `{}` ref_scopes length must match operands (LLP 1228.002 D1.2)",
            op.name
        );
        for (idx, rs) in op.ref_scopes.iter().enumerate() {
            let codec = parse_codec(&op.operands[idx]);
            validate_ref_scope(
                &op.name,
                &format!("op[{idx}]"),
                rs,
                &codec,
                &table_scopes,
                &import_kinds,
            );
        }
        for scope in &op.operand_scopes {
            assert!(
                matches!(
                    scope.as_str(),
                    "Literal"
                        | "JumpTarget"
                        | "CallbackEnd"
                        | "PoolStr"
                        | "DefLocal"
                        | "StdlibEnum"
                        | "EnvKeyEnum"
                        | "LocalSlot"
                        | "ParamSlot"
                        | "ScopeDepth"
                        | "FieldIndex"
                        | "CollectionStatus"
                        | "CollectionWriteSite"
                        | "SessionSlot"
                ),
                "format: opcode `{}` unknown operand_scope `{scope}`",
                op.name
            );
        }
        assert!(
            matches!(
                op.locals_effect.as_str(),
                "None" | "Bind" | "Drop" | "Load" | "Store" | "Callback"
            ),
            "format: opcode `{}` unknown locals_effect `{}`",
            op.name,
            op.locals_effect
        );
        assert!(
            !op.allowed_kinds.is_empty(),
            "format: opcode `{}` allowed_kinds must not be empty",
            op.name
        );
        for k in &op.allowed_kinds {
            assert!(
                matches!(k.as_str(), "Expr" | "Turn" | "Optimistic" | "Init"),
                "format: opcode `{}` unknown allowed_kind `{k}`",
                op.name
            );
        }
        match &op.stack_effect {
            serde_json::Value::String(s) => assert!(
                matches!(
                    s.as_str(),
                    "JumpIfNonePeek"
                        | "Return"
                        | "AbortTurn"
                        | "RecordFields"
                        | "ListItems"
                        | "NativeProps"
                        | "CallArity"
                        | "Op1Pop0"
                        | "Op2Pop0"
                        | "CallbackList"
                ),
                "format: opcode `{}` unknown stack_effect `{s}`",
                op.name
            ),
            serde_json::Value::Object(m) => {
                assert!(
                    m.len() == 2
                        && m.get("pop").and_then(|v| v.as_u64()).is_some()
                        && m.get("push").and_then(|v| v.as_u64()).is_some(),
                    "format: opcode `{}` object stack_effect must have integer `pop` and `push`",
                    op.name
                );
            }
            _ => panic!("format: opcode `{}` invalid stack_effect", op.name),
        }
    }
}

pub(super) fn write_metadata(w: &mut String, schema: &Schema) {
    w.push_str(
        r#"/// Static body kind declared on each `code` column in `format.json` (LLP 1228.000 D2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum BodyKind {
    /// Pure read expression (`bindings.expr`, `derives.body`, `args.expr`, etc.).
    Expr = 0,
    /// Action turn body (`actions.body`); admits state/effect opcodes.
    Turn = 1,
    /// Optimistic update expression; admits params, forbids state/effect opcodes.
    Optimistic = 2,
    /// Slot initializer (`slots.init`); forbids forward slot reads, derives, resources, and effects.
    Init = 3,
}
impl BodyKind {
    /// Bitmask value matching [`Opcode::allowed_kinds`].
    #[inline]
    pub const fn bit(self) -> u8 {
        1u8 << (self as u8)
    }
}

/// Static result arity declared on each `code` column in `format.json` (LLP 1228.000 D2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ResultArity {
    /// Body returns no required value (`0` or `1` stack items at `Return`).
    Zero,
    /// Body returns exactly one value (`1` stack item at `Return`).
    One,
}

/// Per-operand semantic namespace declared in `format.json` (LLP 1228.000 D2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperandScope {
    Literal,
    JumpTarget,
    CallbackEnd,
    PoolStr,
    DefLocal,
    StdlibEnum,
    EnvKeyEnum,
    LocalSlot,
    ParamSlot,
    ScopeDepth,
    FieldIndex,
    CollectionStatus,
    CollectionWriteSite,
    SessionSlot,
}

/// Per-edge operand stack transfer rule declared in `format.json` (LLP 1228.000 D2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StackEffect {
    Fixed { pop: u8, push: u8 },
    JumpIfNonePeek,
    Return,
    AbortTurn,
    RecordFields,
    ListItems,
    NativeProps,
    CallArity,
    Op1Pop0,
    Op2Pop0,
    CallbackList,
}

/// Per-opcode lexical locals transfer rule declared in `format.json` (LLP 1228.000 D2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalsEffect {
    None,
    Bind,
    Drop,
    Load,
    Store,
    Callback,
}

/// One `Code` reference site in a [`Plan`], paired with its static column contract (LLP 1228.000 D2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CodeSite {
    pub code: Code,
    pub kind: BodyKind,
    pub param_arity: u32,
    pub result_arity: ResultArity,
    pub table: &'static str,
    pub row: u32,
    pub field: &'static str,
    /// Owning slot index when `table == "slots" && field == "init"`.
    pub owner_slot: Option<u32>,
    /// Action declared write footprint when `table == "actions" && field == "body"`.
    pub writes: Option<WritesRange>,
}

"#,
    );

    // Extend Opcode with generated contract accessors.
    let _ = writeln!(w, "impl Opcode {{");
    let _ = writeln!(
        w,
        "    /// Bitmask of [`BodyKind`]s in which this opcode is admitted (LLP 1228.000 D2.2)."
    );
    let _ = writeln!(
        w,
        "    pub const fn allowed_kinds(self) -> u8 {{ match self {{"
    );
    for op in &schema.opcodes {
        let mut mask = 0u8;
        for k in &op.allowed_kinds {
            mask |= match k.as_str() {
                "Expr" => 1 << 0,
                "Turn" => 1 << 1,
                "Optimistic" => 1 << 2,
                "Init" => 1 << 3,
                _ => unreachable!(),
            };
        }
        let _ = writeln!(w, "        Opcode::{} => {mask:#04x}u8,", op.name);
    }
    let _ = writeln!(w, "    }} }}");

    let _ = writeln!(
        w,
        "    /// Per-operand semantic scopes matching [`Opcode::operands`] (LLP 1228.000 D2.2)."
    );
    let _ = writeln!(
        w,
        "    pub const fn operand_scopes(self) -> &'static [OperandScope] {{ match self {{"
    );
    for op in &schema.opcodes {
        let scopes: Vec<String> = op
            .operand_scopes
            .iter()
            .map(|s| format!("OperandScope::{s}"))
            .collect();
        let _ = writeln!(
            w,
            "        Opcode::{} => &[{}],",
            op.name,
            scopes.join(", ")
        );
    }
    let _ = writeln!(w, "    }} }}");

    let _ = writeln!(
        w,
        "    /// Per-edge stack transfer rule from `format.json` (LLP 1228.000 D2.2)."
    );
    let _ = writeln!(
        w,
        "    pub const fn stack_effect(self) -> StackEffect {{ match self {{"
    );
    for op in &schema.opcodes {
        let expr = match &op.stack_effect {
            serde_json::Value::String(s) => format!("StackEffect::{s}"),
            serde_json::Value::Object(m) => {
                let pop = m["pop"].as_u64().unwrap();
                let push = m["push"].as_u64().unwrap();
                format!("StackEffect::Fixed {{ pop: {pop}, push: {push} }}")
            }
            _ => unreachable!(),
        };
        let _ = writeln!(w, "        Opcode::{} => {expr},", op.name);
    }
    let _ = writeln!(w, "    }} }}");

    let _ = writeln!(
        w,
        "    /// Locals stack transfer rule from `format.json` (LLP 1228.000 D2.2)."
    );
    let _ = writeln!(
        w,
        "    pub const fn locals_effect(self) -> LocalsEffect {{ match self {{"
    );
    for op in &schema.opcodes {
        let _ = writeln!(
            w,
            "        Opcode::{} => LocalsEffect::{},",
            op.name, op.locals_effect
        );
    }
    let _ = writeln!(w, "    }} }}");
    let _ = writeln!(w, "}}");
    let _ = writeln!(w);
}

pub(super) fn write_each_code_site(w: &mut String, schema: &Schema) {
    let _ = writeln!(
        w,
        "    /// Visit every `Code` reference site in this plan with its static `format.json` body contract (LLP 1228.000 D2.1)."
    );
    let _ = writeln!(
        w,
        "    pub fn each_code_site(&self, f: &mut dyn FnMut(CodeSite)) {{"
    );
    let _ = writeln!(
        w,
        "        let mut arg_arity = vec![0u32; self.args.len()];"
    );
    let _ = writeln!(w, "        for res in &self.resources {{ if !res.each.is_empty() {{ for id in res.args.iter() {{ if let Some(s) = arg_arity.get_mut(id.0 as usize) {{ *s = 1; }} }} for id in res.gate.iter() {{ if let Some(s) = arg_arity.get_mut(id.0 as usize) {{ *s = 1; }} }} if res.each.len >= 2 {{ if let Some(s) = arg_arity.get_mut((res.each.start + 1) as usize) {{ *s = 1; }} }} }} }}");
    for t in &schema.tables {
        for fl in t
            .fields
            .iter()
            .filter(|fl| matches!(parse_codec(&fl.codec), Codec::Code))
        {
            let kind = fl.body_kind.as_deref().unwrap();
            let params_expr = match fl.param_arity_source.as_deref().unwrap() {
                "Zero" => "0u32",
                "One" => "1u32",
                "ActionParams" => "r.params.len",
                "ResourceEach" => "arg_arity[row]",
                _ => unreachable!(),
            };
            let result = fl.result_arity.as_deref().unwrap();
            let kind_expr = if t.name == "slots" && fl.name == "init" {
                "if r.owner.is_some() || r.late { BodyKind::Expr } else { BodyKind::Init }"
                    .to_string()
            } else {
                format!("BodyKind::{kind}")
            };
            let owner_slot = if t.name == "slots" && fl.name == "init" {
                "if r.owner.is_some() || r.late { None } else { Some(row as u32) }"
            } else {
                "None"
            };
            let writes = if t.name == "actions" && fl.name == "body" {
                "Some(r.writes)"
            } else {
                "None"
            };
            let guard = if t.name == "component_event_bindings" && fl.name == "guard_expr" {
                "if !r.has_guard { continue; } "
            } else if t.name == "mutation_policies" && fl.name == "key" {
                "if r.key.len == 0 { continue; } "
            } else {
                ""
            };
            let _ = writeln!(
                w,
                "        for (row, r) in self.{}.iter().enumerate() {{ {guard}f(CodeSite {{ code: r.{}, kind: {kind_expr}, param_arity: {params_expr}, result_arity: ResultArity::{result}, table: \"{}\", row: row as u32, field: \"{}\", owner_slot: {owner_slot}, writes: {writes} }}); }}",
                t.name, fl.name, t.name, fl.name
            );
        }
    }
    let _ = writeln!(w, "    }}");
    write_each_code_site_in_def(w, schema);
    write_hash_local_def_payload(w, schema);
}

fn write_each_code_site_in_def(w: &mut String, schema: &Schema) {
    let _ = writeln!(
        w,
        "    /// Visit every `Code` reference site belonging to `def_id` (`0` = Root + root_global tables, `>= 1` = PIC def slice) generated directly from `format.json` (`LLP 1229.003` D1.3 / D2.2)."
    );
    let _ = writeln!(
        w,
        "    pub fn each_code_site_in_def(&self, def_id: u32, s: &DefSlices, f: &mut dyn FnMut(CodeSite)) {{"
    );
    let _ = writeln!(
        w,
        "        let n_args = DefSlices::len(s.args); let mut arg_arity = vec![0u32; n_args];"
    );
    let _ = writeln!(
        w,
        "        for res in &self.resources[DefSlices::range(s.resources)] {{ if !res.each.is_empty() {{ for id in res.args.iter() {{ if let Some(slot) = arg_arity.get_mut(id.0 as usize) {{ *slot = 1; }} }} for id in res.gate.iter() {{ if let Some(slot) = arg_arity.get_mut(id.0 as usize) {{ *slot = 1; }} }} if res.each.len >= 2 {{ if let Some(slot) = arg_arity.get_mut((res.each.start + 1) as usize) {{ *slot = 1; }} }} }} }}"
    );
    for t in &schema.tables {
        for fl in t
            .fields
            .iter()
            .filter(|fl| matches!(parse_codec(&fl.codec), Codec::Code))
        {
            let kind = fl.body_kind.as_deref().unwrap();
            let result = fl.result_arity.as_deref().unwrap();
            let kind_expr = if t.name == "slots" && fl.name == "init" {
                "if r.owner.is_some() || r.late { BodyKind::Expr } else { BodyKind::Init }"
                    .to_string()
            } else {
                format!("BodyKind::{kind}")
            };
            let writes = if t.name == "actions" && fl.name == "body" {
                "Some(r.writes)"
            } else {
                "None"
            };
            let guard = if t.name == "component_event_bindings" && fl.name == "guard_expr" {
                "if !r.has_guard { continue; } "
            } else if t.name == "mutation_policies" && fl.name == "key" {
                "if r.owner_def != def_id || r.key.len == 0 { continue; } "
            } else {
                ""
            };
            if t.scope == "root_global" {
                let params_expr = match fl.param_arity_source.as_deref().unwrap() {
                    "Zero" => "0u32",
                    "One" => "1u32",
                    "ActionParams" => "r.params.len",
                    "ResourceEach" => "arg_arity.get(row).copied().unwrap_or(0)",
                    _ => unreachable!(),
                };
                let cond = if t.name == "mutation_policies" && fl.name == "key" {
                    "true"
                } else {
                    "def_id == 0"
                };
                let _ = writeln!(
                    w,
                    "        if {cond} {{ for (row, r) in self.{}.iter().enumerate() {{ {guard}f(CodeSite {{ code: r.{}, kind: {kind_expr}, param_arity: {params_expr}, result_arity: ResultArity::{result}, table: \"{}\", row: row as u32, field: \"{}\", owner_slot: None, writes: {writes} }}); }} }}",
                    t.name, fl.name, t.name, fl.name
                );
            } else {
                let params_expr = match fl.param_arity_source.as_deref().unwrap() {
                    "Zero" => "0u32",
                    "One" => "1u32",
                    "ActionParams" => "r.params.len",
                    "ResourceEach" => "arg_arity[li]",
                    _ => unreachable!(),
                };
                let owner_slot = if t.name == "slots" && fl.name == "init" {
                    "if r.owner.is_some() || r.late { None } else { Some(li as u32) }"
                } else {
                    "None"
                };
                if LENT_TABLES.contains(&t.name.as_str()) {
                    let _ = writeln!(
                        w,
                        "        for li in 0..DefSlices::len(s.{}) {{ let abs = s.{}.0 + li; let r = self.{}.get(abs).expect(\"in bounds\"); {guard}f(CodeSite {{ code: r.{}, kind: {kind_expr}, param_arity: {params_expr}, result_arity: ResultArity::{result}, table: \"{}\", row: abs as u32, field: \"{}\", owner_slot: {owner_slot}, writes: {writes} }}); }}",
                        t.name, t.name, t.name, fl.name, t.name, fl.name
                    );
                } else {
                    let _ = writeln!(
                        w,
                        "        for (li, r) in self.{}[DefSlices::range(s.{})].iter().enumerate() {{ let abs = s.{}.0 + li; {guard}f(CodeSite {{ code: r.{}, kind: {kind_expr}, param_arity: {params_expr}, result_arity: ResultArity::{result}, table: \"{}\", row: abs as u32, field: \"{}\", owner_slot: {owner_slot}, writes: {writes} }}); }}",
                        t.name, t.name, t.name, fl.name, t.name, fl.name
                    );
                }
            }
        }
    }
    let _ = writeln!(w, "    }}");
}

fn write_hash_local_def_payload(w: &mut String, schema: &Schema) {
    let _ = writeln!(
        w,
        "    /// Feed every def-local table row and code byte of `def_id` into `put` in canonical `format.json` order (`LLP 1229.003` D1.3 / P15)."
    );
    let _ = writeln!(
        w,
        "    pub fn hash_local_def_payload_bytes(&self, def_id: u32, s: &DefSlices, put: &mut dyn FnMut(&[u8])) {{"
    );
    let _ = writeln!(
        w,
        "        if let Some(d) = self.pic_defs.get(def_id as usize) {{ put(&[u8::from(d.exported)]); put(&d.props_end.to_le_bytes()); put(&d.contexts_end.to_le_bytes()); put(&d.slot_params_end.to_le_bytes()); put(&d.ordinary_derives_end.to_le_bytes()); put(&d.events_end.to_le_bytes()); put(&d.a11y_text_derive.map_or(u32::MAX, |v| v.0).to_le_bytes()); }}"
    );
    let _ = writeln!(
        w,
        "        let code_slice = &self.code[s.code.0..s.code.1]; put(&(code_slice.len() as u32).to_le_bytes()); put(code_slice);"
    );
    for t in &schema.tables {
        if t.scope != "def_sliced" {
            continue;
        }
        let _ = writeln!(
            w,
            "        put(&(DefSlices::len(s.{}) as u32).to_le_bytes());",
            t.name
        );
        if LENT_TABLES.contains(&t.name.as_str()) {
            let _ = writeln!(
                w,
                "        for i in DefSlices::range(s.{}) {{ let r = self.{}.get(i).expect(\"in bounds\");",
                t.name, t.name
            );
        } else {
            let _ = writeln!(
                w,
                "        for r in &self.{}[DefSlices::range(s.{})] {{",
                t.name, t.name
            );
        }
        for f in &t.fields {
            let stmt = match parse_codec(&f.codec) {
                Codec::U8 => format!("put(&[r.{}]);", f.name),
                Codec::U16 => format!("put(&r.{}.to_le_bytes());", f.name),
                Codec::U32 => format!("put(&r.{}.to_le_bytes());", f.name),
                Codec::I32 => format!("put(&r.{}.to_le_bytes());", f.name),
                Codec::U64 => format!("put(&r.{}.to_le_bytes());", f.name),
                Codec::F64 => format!("put(&r.{}.to_bits().to_le_bytes());", f.name),
                Codec::Bool => format!("put(&[u8::from(r.{})]);", f.name),
                Codec::Str => format!("put(&r.{}.0.to_le_bytes());", f.name),
                Codec::OptStr => format!(
                    "put(&r.{}.map_or(u32::MAX, |v| v.0).to_le_bytes());",
                    f.name
                ),
                Codec::Enum(_) => format!("put(&[r.{} as u8]);", f.name),
                Codec::Idx(_) => format!("put(&r.{}.0.to_le_bytes());", f.name),
                Codec::Opt(_) => format!(
                    "put(&r.{}.map_or(u32::MAX, |v| v.0).to_le_bytes());",
                    f.name
                ),
                Codec::Range(_) => format!(
                    "put(&r.{f}.start.to_le_bytes()); put(&r.{f}.len.to_le_bytes());",
                    f = f.name
                ),
                Codec::Code | Codec::Bytes => format!(
                    "put(&r.{f}.offset.to_le_bytes()); put(&r.{f}.len.to_le_bytes());",
                    f = f.name
                ),
            };
            let _ = writeln!(w, "            {stmt}");
        }
        let _ = writeln!(w, "        }}");
    }
    let _ = writeln!(w, "    }}");
}

/// Generate [`DefSlices`] and monotonicity validator directly from `def_sliced` tables in `format.json` (`LLP 1229.003` D1.3 / P15).
pub(super) fn write_def_slices(w: &mut String, schema: &Schema) {
    let sliced: Vec<&str> = schema
        .tables
        .iter()
        .filter(|t| t.scope == "def_sliced")
        .map(|t| t.name.as_str())
        .collect();
    let _ = writeln!(
        w,
        "/// Resolved slice bounds for one definition (`def_id == 0` is `Root`, `def_id >= 1` is a PIC def), generated from `format.json` (`P15`)."
    );
    let _ = writeln!(w, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(w, "pub struct DefSlices {{");
    let _ = writeln!(w, "    /// Owning definition id (`0` = `Root`).");
    let _ = writeln!(w, "    pub def_id: u32,");
    let _ = writeln!(w, "    /// Byte slice inside `plan.code`.");
    let _ = writeln!(w, "    pub code: (usize, usize),");
    for name in &sliced {
        let _ = writeln!(w, "    /// Slice inside `plan.{name}`.");
        let _ = writeln!(w, "    pub {name}: (usize, usize),");
    }
    let _ = writeln!(w, "}}");
    let _ = writeln!(w, "impl DefSlices {{");
    let _ = writeln!(
        w,
        "    /// Convert a `(start, end)` pair into a `Range<usize>`."
    );
    let _ = writeln!(
        w,
        "    #[inline] pub const fn range(bounds: (usize, usize)) -> core::ops::Range<usize> {{ bounds.0..bounds.1 }}"
    );
    let _ = writeln!(w, "    /// Length of a `(start, end)` slice.");
    let _ = writeln!(
        w,
        "    #[inline] pub const fn len(bounds: (usize, usize)) -> usize {{ bounds.1.saturating_sub(bounds.0) }}"
    );
    let _ = writeln!(w, "    /// Compute the slice bounds of `def_id` in `plan`.");
    let _ = writeln!(
        w,
        "    pub fn of(plan: &Plan, def_id: u32) -> Option<Self> {{"
    );
    let _ = writeln!(w, "        if plan.pic_defs.is_empty() {{");
    let _ = writeln!(w, "            if def_id != 0 {{ return None; }}");
    let _ = writeln!(
        w,
        "            return Some(Self {{ def_id: 0, code: (0, plan.code.len()),"
    );
    for name in &sliced {
        let _ = writeln!(w, "                {name}: (0, plan.{name}.len()),");
    }
    let _ = writeln!(w, "            }});");
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "        let d = def_id as usize;");
    let _ = writeln!(w, "        let cur = plan.pic_defs.get(d)?;");
    let _ = writeln!(
        w,
        "        let prev = d.checked_sub(1).and_then(|p| plan.pic_defs.get(p));"
    );
    let _ = writeln!(
        w,
        "        let pair = |f: fn(&PicDefsRow) -> u32| -> (usize, usize) {{ (prev.map_or(0, f) as usize, f(cur) as usize) }};"
    );
    let _ = writeln!(
        w,
        "        Some(Self {{ def_id, code: pair(|r| r.code_end),"
    );
    for name in &sliced {
        let _ = writeln!(w, "            {name}: pair(|r| r.{name}_end),");
    }
    let _ = writeln!(w, "        }})");
    let _ = writeln!(w, "    }}");
    let _ = writeln!(
        w,
        "    /// Validate monotonic non-decreasing `pic_defs.*_end` bounds and exact final table coverage (`P15`)."
    );
    let _ = writeln!(
        w,
        "    pub fn validate_monotonic(plan: &Plan) -> Result<(), PlanError> {{"
    );
    let _ = writeln!(w, "        let mut prev_code = 0u32;");
    for name in &sliced {
        let _ = writeln!(w, "        let mut prev_{name} = 0u32;");
    }
    let _ = writeln!(
        w,
        "        for (i, d) in plan.pic_defs.iter().enumerate() {{"
    );
    let _ = writeln!(w, "            let row = i as u32;");
    let _ = writeln!(
        w,
        "            if d.code_end < prev_code || (d.code_end as usize) > plan.code.len() {{ return Err(PlanError::BadReference {{ table: \"pic_defs\", row, field: \"code_end\" }}); }} prev_code = d.code_end;"
    );
    for name in &sliced {
        let _ = writeln!(
            w,
            "            if d.{name}_end < prev_{name} || (d.{name}_end as usize) > plan.{name}.len() {{ return Err(PlanError::BadReference {{ table: \"pic_defs\", row, field: \"{name}_end\" }}); }} prev_{name} = d.{name}_end;"
        );
    }
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "        if let Some(last) = plan.pic_defs.last() {{");
    let _ = writeln!(w, "            let row = (plan.pic_defs.len() - 1) as u32;");
    let _ = writeln!(
        w,
        "            if (last.code_end as usize) != plan.code.len() {{ return Err(PlanError::BadReference {{ table: \"pic_defs\", row, field: \"code_end\" }}); }}"
    );
    for name in &sliced {
        let _ = writeln!(
            w,
            "            if (last.{name}_end as usize) != plan.{name}.len() {{ return Err(PlanError::BadReference {{ table: \"pic_defs\", row, field: \"{name}_end\" }}); }}"
        );
    }
    let _ = writeln!(w, "        }}");
    let _ = writeln!(w, "        Ok(())");
    let _ = writeln!(w, "    }}");
    let _ = writeln!(w, "}}");
    let _ = writeln!(w);
}
