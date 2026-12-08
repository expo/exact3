//! Generates `format.json` body-contract and per-opcode verification metadata
//! (`BodyKind`, `ResultArity`, `OperandScope`, `StackEffect`, `LocalsEffect`,
//! `CodeSite`, `Opcode::*`, and `Plan::each_code_site`) from `tables/format.json`
//! (LLP 1228.000 D2).

use super::{parse_codec, Codec, Schema};
use std::fmt::Write as _;

pub(super) fn validate_metadata(schema: &Schema) {
    for t in &schema.tables {
        for f in &t.fields {
            let is_code = matches!(parse_codec(&f.codec), Codec::Code);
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
                    matches!(params, "Zero" | "ActionParams" | "ResourceEach"),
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
                        | "LocalSlot"
                        | "ParamSlot"
                        | "ScopeDepth"
                        | "FieldIndex"
                        | "CollectionStatus"
                        | "CollectionWriteSite"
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
    LocalSlot,
    ParamSlot,
    ScopeDepth,
    FieldIndex,
    CollectionStatus,
    CollectionWriteSite,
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
            let _ = writeln!(
                w,
                "        for (row, r) in self.{}.iter().enumerate() {{ f(CodeSite {{ code: r.{}, kind: {kind_expr}, param_arity: {params_expr}, result_arity: ResultArity::{result}, table: \"{}\", row: row as u32, field: \"{}\", owner_slot: {owner_slot}, writes: {writes} }}); }}",
                t.name, fl.name, t.name, fl.name
            );
        }
    }
    let _ = writeln!(w, "    }}");
}
