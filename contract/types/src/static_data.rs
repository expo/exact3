//! Build-time static JSON / text decoding and type validation (`LLP 1234` D2/D3).
//!
//! Includes a self-contained `#![forbid(unsafe_code)]` RFC 8259 strict JSON
//! parser that rejects duplicate object keys (`data-duplicate-key`), non-finite
//! numbers, trailing garbage, and excessive nesting depth (`> MAX_TYPE_DEPTH`),
//! and validates decoded values against resolved Contract types (`shape`,
//! `enum`, `option`, `T[]`, `T[N]`, `Id`, and `where` refinements) producing
//! canonical `exact_plan::Value`s and RFC 6901 JSON Pointer diagnostics.

use crate::bounds::MAX_TYPE_DEPTH;
use crate::{err, Shapes, Ty, TypeError};
use contract_syntax::ast::vnext::{
    DataDecl, RefinementKind, RefinementTarget, ScalarRefinement, StaticDataFormat,
};
use contract_syntax::{File, IdCarrier, Span};
use exact_plan::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Maximum value nodes materialized from one static JSON file (`LLP 1234` D2).
const MAX_VALUE_NODES: usize = 1 << 24;
/// Maximum string byte length (`exact-plan` / VM `MAX_STRING`, 16 MiB).
const MAX_STRING_BYTES: usize = 16 * 1024 * 1024;

/// Parsed strict RFC 8259 JSON AST with preserved key order and duplicate-key rejection.
#[derive(Debug)]
enum JsonVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
}

/// Parse, validate, and register all `data` declarations on `shapes`.
pub(crate) fn declare(file: &File, shapes: &mut Shapes) -> Result<(), TypeError> {
    let decls = file.data_decls();
    if decls.is_empty() {
        return Ok(());
    }
    let refinements = file
        .names
        .vnext()
        .map(|v| v.refinements.as_slice())
        .unwrap_or(&[]);

    // Index shape-field refinements and top-level data refinements.
    let mut field_refinements: BTreeMap<(&str, &str), &ScalarRefinement> = BTreeMap::new();
    let mut data_refinements: BTreeMap<&str, &ScalarRefinement> = BTreeMap::new();
    for r in refinements {
        match &r.target {
            RefinementTarget::ShapeField { shape, field } => {
                field_refinements.insert((shape.as_str(), field.as_str()), r);
            }
            RefinementTarget::Data { name } => {
                data_refinements.insert(name.as_str(), r);
            }
            _ => {}
        }
    }

    for decl in decls {
        validate_one(decl, shapes, &field_refinements, &data_refinements)?;
    }
    Ok(())
}

fn validate_one(
    decl: &DataDecl,
    shapes: &mut Shapes,
    field_refinements: &BTreeMap<(&str, &str), &ScalarRefinement>,
    data_refinements: &BTreeMap<&str, &ScalarRefinement>,
) -> Result<(), TypeError> {
    if shapes.declared.contains(&decl.name)
        || shapes.map.contains_key(&decl.name)
        || shapes.tagged_enums.contains_key(&decl.name)
        || shapes.fns.contains_key(&decl.name)
        || shapes.static_data.contains_key(&decl.name)
    {
        return err(
            "type-duplicate-data",
            format!(
                "`data {}` collides with an existing shape, enum, fn, or data binding",
                decl.name
            ),
            decl.span,
        );
    }

    let ty = shapes.resolve_value(&decl.ty, &format!("data `{}`", decl.name))?;
    // Explicitly check for nested option in case any path bypassed `bounded`.
    if has_nested_option(&ty) {
        return err(
            "data-nested-option",
            format!(
                "`data {}` declares nested option `{ty}`, which is not permitted in static data",
                decl.name
            ),
            decl.ty.span(),
        );
    }

    if let Some(expr) = &decl.inline_expr {
        let display = format!("data {}", decl.name);
        let mut eval = InlineEval {
            shapes,
            field_refinements,
            display: &display,
            nodes: 0,
        };
        let value = eval.eval(expr, &ty, "")?;
        if let Some(r) = data_refinements.get(decl.name.as_str()) {
            check_refinement_value(&value, &r.kind, "", &display, decl.span)?;
        }
        let bytes: std::sync::Arc<[u8]> = value.to_bytes().into();
        shapes.static_data.insert(decl.name.clone(), (ty, bytes));
        return Ok(());
    }

    let Some(loaded) = &decl.loaded else {
        return err(
            "data-unresolved-path",
            format!(
                "`data {} from \"{}\"` has no loaded file contents: compile by file path (`compile_path`)",
                decl.name, decl.path
            ),
            decl.path_span,
        );
    };

    let display = &loaded.display_path;
    let value = match loaded.format {
        StaticDataFormat::Text => {
            if !matches!(ty, Ty::String) {
                return err(
                    "data-text-type",
                    format!(
                        "`data {}` from `{display}` is a text/Markdown file and must have type `string`, not `{ty}`",
                        decl.name
                    ),
                    decl.ty.span(),
                );
            }
            if loaded.text.len() > MAX_STRING_BYTES {
                return err(
                    "data-file-too-large",
                    format!(
                        "`data {}` from `{display}` exceeds the maximum string length ({MAX_STRING_BYTES} bytes)",
                        decl.name
                    ),
                    decl.path_span,
                );
            }
            let val = Value::str(&loaded.text);
            if let Some(r) = data_refinements.get(decl.name.as_str()) {
                check_refinement_value(&val, &r.kind, "", display, decl.span)?;
            }
            val
        }
        StaticDataFormat::Json => {
            let mut parser = JsonParser::new(&loaded.text, display, decl.path_span);
            let parsed = parser.parse_root()?;
            let mut validator = Validator {
                shapes,
                field_refinements,
                display,
                span: decl.span,
                nodes: 0,
            };
            let val = validator.validate(&parsed, &ty, "")?;
            if let Some(r) = data_refinements.get(decl.name.as_str()) {
                check_refinement_value(&val, &r.kind, "", display, decl.span)?;
            }
            val
        }
    };

    let bytes: std::sync::Arc<[u8]> = value.to_bytes().into();
    shapes.static_data.insert(decl.name.clone(), (ty, bytes));
    Ok(())
}

fn has_nested_option(ty: &Ty) -> bool {
    match ty {
        Ty::Option(inner) => matches!(**inner, Ty::Option(_)) || has_nested_option(inner),
        Ty::List(inner) | Ty::BoundedList(inner, _) => has_nested_option(inner),
        _ => false,
    }
}

struct Validator<'a> {
    shapes: &'a Shapes,
    field_refinements: &'a BTreeMap<(&'a str, &'a str), &'a ScalarRefinement>,
    display: &'a str,
    span: Span,
    nodes: usize,
}

impl<'a> Validator<'a> {
    fn bump(&mut self, ptr: &str) -> Result<(), TypeError> {
        self.nodes += 1;
        if self.nodes > MAX_VALUE_NODES {
            return err(
                "data-too-large",
                format!(
                    "`{}` at `{}`: static data exceeds the maximum node count ({MAX_VALUE_NODES})",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            );
        }
        Ok(())
    }

    fn validate(&mut self, json: &JsonVal, ty: &Ty, ptr: &str) -> Result<Value, TypeError> {
        self.bump(ptr)?;
        match ty {
            Ty::Number => match json {
                JsonVal::Num(n) if n.is_finite() => Ok(Value::Number(*n)),
                _ => self.mismatch(ptr, "number", json),
            },
            Ty::String => match json {
                JsonVal::Str(s) => {
                    if s.len() > MAX_STRING_BYTES {
                        return err(
                            "data-too-large",
                            format!(
                                "`{}` at `{}`: string exceeds maximum length ({MAX_STRING_BYTES} bytes)",
                                self.display,
                                shown_ptr(ptr)
                            ),
                            self.span,
                        );
                    }
                    Ok(Value::str(s))
                }
                _ => self.mismatch(ptr, "string", json),
            },
            Ty::Bool => match json {
                JsonVal::Bool(b) => Ok(Value::Bool(*b)),
                _ => self.mismatch(ptr, "bool", json),
            },
            Ty::Unit => match json {
                JsonVal::Null => Ok(Value::Unit),
                _ => self.mismatch(ptr, "unit (null)", json),
            },
            Ty::Enum(allowed) => match json {
                JsonVal::Str(s) => {
                    if allowed.iter().any(|a| a == s) {
                        Ok(Value::str(s))
                    } else {
                        let choices = allowed
                            .iter()
                            .map(|a| format!("\"{a}\""))
                            .collect::<Vec<_>>()
                            .join(", ");
                        err(
                            "data-enum-value",
                            format!(
                                "`{}` at `{}`: invalid enum value \"{s}\"; expected one of {choices}",
                                self.display,
                                shown_ptr(ptr)
                            ),
                            self.span,
                        )
                    }
                }
                _ => self.mismatch(ptr, "enum string", json),
            },
            Ty::Id(_, carrier) => match (carrier, json) {
                (IdCarrier::String, JsonVal::Str(s)) => Ok(Value::str(s)),
                (IdCarrier::Number, JsonVal::Num(n)) if n.is_finite() => Ok(Value::Number(*n)),
                (IdCarrier::String, _) => self.mismatch(ptr, "string Id", json),
                (IdCarrier::Number, _) => self.mismatch(ptr, "number Id", json),
            },
            Ty::Option(inner) => {
                if matches!(**inner, Ty::Option(_)) {
                    return err(
                        "data-nested-option",
                        format!(
                            "`{}` at `{}`: nested option `{ty}` is not permitted",
                            self.display,
                            shown_ptr(ptr)
                        ),
                        self.span,
                    );
                }
                match json {
                    JsonVal::Null => Ok(Value::Option(None)),
                    other => Ok(Value::some(self.validate(other, inner, ptr)?)),
                }
            }
            Ty::List(elem) => self.validate_list(json, elem, None, ptr),
            Ty::BoundedList(elem, max) => self.validate_list(json, elem, Some(*max), ptr),
            Ty::Record(shape_name) => self.validate_record(json, shape_name, ptr),
            Ty::TaggedEnum(enum_name) => self.validate_tagged_enum(json, enum_name, ptr),
            Ty::Action(_) | Ty::Unknown => err(
                "data-unsupported-type",
                format!(
                    "`{}` at `{}`: type `{ty}` cannot be loaded from static data",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            ),
        }
    }

    fn validate_list(
        &mut self,
        json: &JsonVal,
        elem: &Ty,
        max: Option<u32>,
        ptr: &str,
    ) -> Result<Value, TypeError> {
        let JsonVal::Arr(items) = json else {
            return self.mismatch(ptr, "array", json);
        };
        if let Some(limit) = max {
            if items.len() > limit as usize {
                return err(
                    "data-list-maximum",
                    format!(
                        "`{}` at `{}`: array has {} items, exceeding maximum `{limit}`",
                        self.display,
                        shown_ptr(ptr),
                        items.len()
                    ),
                    self.span,
                );
            }
        }
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let child_ptr = format!("{ptr}/{i}");
            out.push(self.validate(item, elem, &child_ptr)?);
        }
        Ok(Value::list(out))
    }

    fn validate_record(
        &mut self,
        json: &JsonVal,
        shape_name: &str,
        ptr: &str,
    ) -> Result<Value, TypeError> {
        let JsonVal::Obj(entries) = json else {
            return self.mismatch(ptr, &format!("object (`shape {shape_name}`)"), json);
        };
        let Some(fields) = self.shapes.map.get(shape_name) else {
            return err(
                "data-unsupported-type",
                format!(
                    "`{}` at `{}`: unknown shape `{shape_name}`",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            );
        };
        let mut by_key: BTreeMap<&str, &JsonVal> = BTreeMap::new();
        for (k, v) in entries {
            if !fields.iter().any(|(fname, _)| fname == k) {
                let child_ptr = append_ptr(ptr, k);
                return err(
                    "data-unknown-field",
                    format!(
                        "`{}` at `{}`: unknown field `{k}` on `shape {shape_name}`",
                        self.display,
                        shown_ptr(&child_ptr)
                    ),
                    self.span,
                );
            }
            by_key.insert(k.as_str(), v);
        }
        let mut out = Vec::with_capacity(fields.len());
        for (fname, fty) in fields {
            let child_ptr = append_ptr(ptr, fname);
            let val = match by_key.get(fname.as_str()) {
                Some(jval) => self.validate(jval, fty, &child_ptr)?,
                None => match fty {
                    Ty::Option(_) => Value::Option(None),
                    _ => {
                        return err(
                            "data-missing-field",
                            format!(
                                "`{}` at `{}`: missing required field `{fname}` (`{fty}`) on `shape {shape_name}`",
                                self.display,
                                shown_ptr(&child_ptr)
                            ),
                            self.span,
                        );
                    }
                },
            };
            if let Some(r) = self.field_refinements.get(&(shape_name, fname.as_str())) {
                check_refinement_value(&val, &r.kind, &child_ptr, self.display, self.span)?;
            }
            out.push(val);
        }
        Ok(Value::record(out))
    }

    fn validate_tagged_enum(
        &mut self,
        json: &JsonVal,
        enum_name: &str,
        ptr: &str,
    ) -> Result<Value, TypeError> {
        let Some(variants) = self.shapes.tagged_enums.get(enum_name) else {
            return err(
                "data-unsupported-type",
                format!(
                    "`{}` at `{}`: unknown enum `{enum_name}`",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            );
        };
        let Some(flat_fields) = self.shapes.enum_record_fields(enum_name) else {
            return err(
                "data-unsupported-type",
                format!(
                    "`{}` at `{}`: unknown enum `{enum_name}`",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            );
        };

        let (variant_name, obj_entries): (&str, Option<&[(String, JsonVal)]>) = match json {
            JsonVal::Str(s) => (s.as_str(), None),
            JsonVal::Obj(entries) => {
                let tag = entries.iter().find(|(k, _)| k == "$").map(|(_, v)| v);
                let Some(JsonVal::Str(vname)) = tag else {
                    return err(
                        "data-enum-variant",
                        format!(
                            "`{}` at `{}`: tagged enum `{enum_name}` object must contain string field `\"$\"` naming the variant",
                            self.display,
                            shown_ptr(ptr)
                        ),
                        self.span,
                    );
                };
                (vname.as_str(), Some(entries.as_slice()))
            }
            _ => {
                return err(
                    "data-enum-variant",
                    format!(
                        "`{}` at `{}`: expected tagged enum `{enum_name}` object or unit variant string, got {}",
                        self.display,
                        shown_ptr(ptr),
                        json_kind(json)
                    ),
                    self.span,
                );
            }
        };

        let Some((_, vfields)) = variants.iter().find(|(v, _)| v == variant_name) else {
            let choices = variants
                .iter()
                .map(|(v, _)| format!("\"{v}\""))
                .collect::<Vec<_>>()
                .join(", ");
            return err(
                "data-enum-variant",
                format!(
                    "`{}` at `{}`: `{enum_name}` has no variant `{variant_name}`; declared variants: {choices}",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            );
        };

        if obj_entries.is_none() && !vfields.is_empty() {
            return err(
                "data-enum-variant",
                format!(
                    "`{}` at `{}`: variant `{enum_name}.{variant_name}` carries {} field(s) and must be a JSON object `{{ \"$\": \"{variant_name}\", ... }}`",
                    self.display,
                    shown_ptr(ptr),
                    vfields.len()
                ),
                self.span,
            );
        }

        // Build flattened tagged record matching `contract_lower`'s representation:
        // field 0 is the variant tag string, active variant fields hold their validated
        // values, inactive variant fields hold their canonical zero values.
        let mut flat = Vec::with_capacity(flat_fields.len());
        flat.push(Value::str(variant_name));
        for (_, fty) in flat_fields.iter().skip(1) {
            flat.push(zero_value(fty, self.shapes));
        }

        if let Some(entries) = obj_entries {
            let mut by_key: BTreeMap<&str, &JsonVal> = BTreeMap::new();
            for (k, v) in entries {
                if k == "$" {
                    continue;
                }
                if !vfields.iter().any(|(fname, _)| fname == k) {
                    let child_ptr = append_ptr(ptr, k);
                    return err(
                        "data-unknown-field",
                        format!(
                            "`{}` at `{}`: unknown field `{k}` on `{enum_name}.{variant_name}`",
                            self.display,
                            shown_ptr(&child_ptr)
                        ),
                        self.span,
                    );
                }
                by_key.insert(k.as_str(), v);
            }
            let offset = self
                .shapes
                .enum_variant_offset(enum_name, variant_name)
                .unwrap_or(1);
            for (i, (fname, fty)) in vfields.iter().enumerate() {
                let child_ptr = append_ptr(ptr, fname);
                let val = match by_key.get(fname.as_str()) {
                    Some(jval) => self.validate(jval, fty, &child_ptr)?,
                    None => match fty {
                        Ty::Option(_) => Value::Option(None),
                        _ => {
                            return err(
                                "data-missing-field",
                                format!(
                                    "`{}` at `{}`: missing required field `{fname}` (`{fty}`) on `{enum_name}.{variant_name}`",
                                    self.display,
                                    shown_ptr(&child_ptr)
                                ),
                                self.span,
                            );
                        }
                    },
                };
                flat[offset + i] = val;
            }
        }

        Ok(Value::record(flat))
    }

    fn mismatch(&self, ptr: &str, expected: &str, got: &JsonVal) -> Result<Value, TypeError> {
        err(
            "data-type-mismatch",
            format!(
                "`{}` at `{}`: expected {expected}, got {}",
                self.display,
                shown_ptr(ptr),
                json_kind(got)
            ),
            self.span,
        )
    }
}

/// Canonical zero value matching `contract_lower` / `exact_runner::zero` for inactive
/// tagged-enum payload slots.
fn zero_value(ty: &Ty, shapes: &Shapes) -> Value {
    match ty {
        Ty::Number | Ty::Id(_, IdCarrier::Number) => Value::Number(0.0),
        Ty::Bool => Value::Bool(false),
        Ty::String | Ty::Id(_, IdCarrier::String) => Value::str(""),
        Ty::Enum(vals) => Value::str(vals.first().map_or("", String::as_str)),
        Ty::Unit | Ty::Action(_) | Ty::Unknown => Value::Unit,
        Ty::Option(_) => Value::Option(None),
        Ty::List(_) | Ty::BoundedList(_, _) => Value::list(Vec::new()),
        Ty::Record(name) => {
            let fields = shapes
                .map
                .get(name)
                .map(|fs| fs.iter().map(|(_, ft)| zero_value(ft, shapes)).collect())
                .unwrap_or_default();
            Value::record(fields)
        }
        Ty::TaggedEnum(name) => {
            let fields = shapes
                .enum_record_fields(name)
                .map(|fs| fs.iter().map(|(_, ft)| zero_value(ft, shapes)).collect())
                .unwrap_or_default();
            Value::record(fields)
        }
    }
}

fn check_refinement_value(
    val: &Value,
    kind: &RefinementKind,
    ptr: &str,
    display: &str,
    span: Span,
) -> Result<(), TypeError> {
    match kind {
        RefinementKind::Range { min, max } => {
            if let Some(n) = val.as_number() {
                if !n.is_finite() || n < *min || n > *max {
                    return err(
                        "data-refinement-violated",
                        format!(
                            "`{display}` at `{}`: value {n} violates `where {min}..{max}`",
                            shown_ptr(ptr)
                        ),
                        span,
                    );
                }
            }
        }
        RefinementKind::NonEmpty => match val {
            v if v.as_str().is_some_and(str::is_empty) => {
                return err(
                    "data-refinement-violated",
                    format!(
                        "`{display}` at `{}`: empty string violates `where !isEmpty`",
                        shown_ptr(ptr)
                    ),
                    span,
                );
            }
            Value::List(items) if items.is_empty() => {
                return err(
                    "data-refinement-violated",
                    format!(
                        "`{display}` at `{}`: empty list violates `where !isEmpty`",
                        shown_ptr(ptr)
                    ),
                    span,
                );
            }
            _ => {}
        },
    }
    Ok(())
}

fn json_kind(v: &JsonVal) -> &'static str {
    match v {
        JsonVal::Null => "null",
        JsonVal::Bool(_) => "bool",
        JsonVal::Num(_) => "number",
        JsonVal::Str(_) => "string",
        JsonVal::Arr(_) => "array",
        JsonVal::Obj(_) => "object",
    }
}

/// Format an RFC 6901 JSON Pointer segment (`~` -> `~0`, `/` -> `~1`).
fn append_ptr(base: &str, segment: &str) -> String {
    let mut out = String::with_capacity(base.len() + 1 + segment.len());
    out.push_str(base);
    out.push('/');
    for ch in segment.chars() {
        match ch {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            other => out.push(other),
        }
    }
    out
}

fn shown_ptr(ptr: &str) -> &str {
    if ptr.is_empty() {
        "/"
    } else {
        ptr
    }
}

// ---------------------------------------------------------------------------
// Strict RFC 8259 JSON parser (`#![forbid(unsafe_code)]`, duplicate-key safe)
// ---------------------------------------------------------------------------

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    display: &'a str,
    span: Span,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str, display: &'a str, span: Span) -> Self {
        // Strip optional UTF-8 BOM only if not present? RFC 8259 forbids BOM; keep strict.
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            display,
            span,
        }
    }

    fn err<T>(&self, id: &'static str, msg: impl Into<String>) -> Result<T, TypeError> {
        let (line, col) = self.line_col();
        err(
            id,
            format!("`{}`:{line}:{col}: {}", self.display, msg.into()),
            self.span,
        )
    }

    fn line_col(&self) -> (usize, usize) {
        let mut end = self.pos.min(self.src.len());
        while end > 0 && !self.src.is_char_boundary(end) {
            end -= 1;
        }
        let prefix = &self.src[..end];
        let mut line = 1usize;
        let mut col = 1usize;
        for b in prefix.bytes() {
            if b == b'\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
        }
        (line, col)
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_root(&mut self) -> Result<JsonVal, TypeError> {
        self.skip_ws();
        let val = self.parse_value(0, "")?;
        self.skip_ws();
        if self.pos < self.bytes.len() {
            return self.err(
                "data-invalid-json",
                "unexpected trailing characters after JSON value",
            );
        }
        Ok(val)
    }

    fn parse_value(&mut self, depth: u32, ptr: &str) -> Result<JsonVal, TypeError> {
        self.skip_ws();
        let Some(b) = self.peek() else {
            return self.err("data-invalid-json", "unexpected end of JSON input");
        };
        match b {
            b'n' => self.parse_lit(b"null", JsonVal::Null),
            b't' => self.parse_lit(b"true", JsonVal::Bool(true)),
            b'f' => self.parse_lit(b"false", JsonVal::Bool(false)),
            b'"' => self.parse_string().map(JsonVal::Str),
            b'-' | b'0'..=b'9' => self.parse_number(ptr),
            b'[' => self.parse_array(depth + 1, ptr),
            b'{' => self.parse_object(depth + 1, ptr),
            _ => self.err(
                "data-invalid-json",
                format!(
                    "unexpected character `{}` in JSON",
                    self.src[self.pos..].chars().next().unwrap_or('?')
                ),
            ),
        }
    }

    fn parse_lit(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, TypeError> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            self.err("data-invalid-json", "invalid JSON literal")
        }
    }

    fn parse_array(&mut self, depth: u32, ptr: &str) -> Result<JsonVal, TypeError> {
        if depth > MAX_TYPE_DEPTH {
            return err(
                "data-too-deep",
                format!(
                    "`{}` at `{}`: JSON nesting exceeds maximum depth ({MAX_TYPE_DEPTH})",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            );
        }
        self.pos += 1; // '['
        self.skip_ws();
        let mut out = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Arr(out));
        }
        loop {
            let child_ptr = format!("{ptr}/{}", out.len());
            out.push(self.parse_value(depth, &child_ptr)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Arr(out));
                }
                _ => return self.err("data-invalid-json", "expected `,` or `]` in JSON array"),
            }
        }
    }

    fn parse_object(&mut self, depth: u32, ptr: &str) -> Result<JsonVal, TypeError> {
        if depth > MAX_TYPE_DEPTH {
            return err(
                "data-too-deep",
                format!(
                    "`{}` at `{}`: JSON nesting exceeds maximum depth ({MAX_TYPE_DEPTH})",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            );
        }
        self.pos += 1; // '{'
        self.skip_ws();
        let mut out = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Obj(out));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return self.err("data-invalid-json", "expected quoted object key in JSON");
            }
            let key = self.parse_string()?;
            let child_ptr = append_ptr(ptr, &key);
            if !seen.insert(key.clone()) {
                return err(
                    "data-duplicate-key",
                    format!(
                        "`{}` at `{}`: duplicate JSON object key `{key}`",
                        self.display,
                        shown_ptr(&child_ptr)
                    ),
                    self.span,
                );
            }
            self.skip_ws();
            if self.peek() != Some(b':') {
                return self.err("data-invalid-json", "expected `:` after JSON object key");
            }
            self.pos += 1;
            let val = self.parse_value(depth, &child_ptr)?;
            out.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Obj(out));
                }
                _ => return self.err("data-invalid-json", "expected `,` or `}` in JSON object"),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, TypeError> {
        self.pos += 1; // opening '"'
        let mut out = String::new();
        let mut chunk_start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    out.push_str(&self.src[chunk_start..self.pos]);
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    out.push_str(&self.src[chunk_start..self.pos]);
                    self.pos += 1;
                    let Some(&esc) = self.bytes.get(self.pos) else {
                        return self.err("data-invalid-json", "unterminated escape in JSON string");
                    };
                    if esc >= 0x80 {
                        return self.err(
                            "data-invalid-json",
                            "invalid escape sequence in JSON string",
                        );
                    }
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&code) {
                                // High surrogate: must be followed by `\u` + low surrogate.
                                if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                    return self.err(
                                        "data-invalid-json",
                                        "unpaired UTF-16 high surrogate in JSON string",
                                    );
                                }
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return self.err(
                                        "data-invalid-json",
                                        "invalid UTF-16 low surrogate in JSON string",
                                    );
                                }
                                let scalar = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                char::from_u32(scalar).ok_or_else(|| TypeError {
                                    id: "data-invalid-json",
                                    message: format!(
                                        "`{}`: invalid Unicode scalar in JSON string",
                                        self.display
                                    ),
                                    span: self.span,
                                })?
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return self.err(
                                    "data-invalid-json",
                                    "unpaired UTF-16 low surrogate in JSON string",
                                );
                            } else {
                                char::from_u32(code as u32).ok_or_else(|| TypeError {
                                    id: "data-invalid-json",
                                    message: format!(
                                        "`{}`: invalid Unicode escape in JSON string",
                                        self.display
                                    ),
                                    span: self.span,
                                })?
                            };
                            out.push(ch);
                        }
                        _ => {
                            return self.err(
                                "data-invalid-json",
                                "invalid escape sequence in JSON string",
                            );
                        }
                    }
                    chunk_start = self.pos;
                }
                0x00..=0x1F => {
                    return self.err(
                        "data-invalid-json",
                        "unescaped control character in JSON string",
                    );
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        self.err("data-invalid-json", "unterminated JSON string")
    }

    fn parse_hex4(&mut self) -> Result<u16, TypeError> {
        let Some(slice) = self.src.get(self.pos..self.pos + 4) else {
            return self.err(
                "data-invalid-json",
                "incomplete `\\uXXXX` escape in JSON string",
            );
        };
        let value = u16::from_str_radix(slice, 16).map_err(|_| TypeError {
            id: "data-invalid-json",
            message: format!("`{}`: invalid `\\uXXXX` hex escape `{slice}`", self.display),
            span: self.span,
        })?;
        self.pos += 4;
        Ok(value)
    }

    fn parse_number(&mut self, ptr: &str) -> Result<JsonVal, TypeError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return self.err("data-invalid-json", "leading zero in JSON number");
                }
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return self.err("data-invalid-json", "invalid JSON number"),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return self.err(
                    "data-invalid-json",
                    "expected digit after decimal point in JSON number",
                );
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return self.err(
                    "data-invalid-json",
                    "expected digit in JSON number exponent",
                );
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let raw = &self.src[start..self.pos];
        let num: f64 = raw.parse().map_err(|_| TypeError {
            id: "data-invalid-json",
            message: format!(
                "`{}` at `{}`: invalid JSON number `{raw}`",
                self.display,
                shown_ptr(ptr)
            ),
            span: self.span,
        })?;
        if !num.is_finite() {
            return err(
                "data-type-mismatch",
                format!(
                    "`{}` at `{}`: number `{raw}` overflows IEEE-754 finite range",
                    self.display,
                    shown_ptr(ptr)
                ),
                self.span,
            );
        }
        Ok(JsonVal::Num(num))
    }
}

/// Compile-time pure constant evaluator for inline `data NAME: T = expr` (`LLP 1254.001` D1).
struct InlineEval<'a> {
    shapes: &'a Shapes,
    field_refinements: &'a BTreeMap<(&'a str, &'a str), &'a ScalarRefinement>,
    display: &'a str,
    nodes: usize,
}

impl<'a> InlineEval<'a> {
    fn bump(&mut self, span: Span, ptr: &str) -> Result<(), TypeError> {
        self.nodes += 1;
        if self.nodes > MAX_VALUE_NODES {
            return err(
                "data-too-large",
                format!(
                    "`{}` at `{}`: static data exceeds the maximum node count ({MAX_VALUE_NODES})",
                    self.display,
                    shown_ptr(ptr)
                ),
                span,
            );
        }
        Ok(())
    }

    fn eval(
        &mut self,
        expr: &contract_syntax::Expr,
        ty: &Ty,
        ptr: &str,
    ) -> Result<Value, TypeError> {
        use contract_syntax::{Expr, UnOp};
        self.bump(expr.span(), ptr)?;

        if let Expr::Ident(name, span) = expr {
            if let Some((other_ty, bytes)) = self.shapes.static_data.get(name) {
                if !types_compatible(other_ty, ty) {
                    return err(
                        "data-type-mismatch",
                        format!(
                            "`{}` at `{}`: `data {name}` has type `{other_ty}`, expected `{ty}`",
                            self.display,
                            shown_ptr(ptr)
                        ),
                        *span,
                    );
                }
                return Value::from_bytes(bytes).map_err(|e| TypeError {
                    id: "data-invalid-value",
                    message: format!("`{}`: failed to decode `data {name}`: {e:?}", self.display),
                    span: *span,
                });
            }
        }

        match ty {
            Ty::Number => match expr {
                Expr::Number(n, span) => {
                    if !n.is_finite() {
                        return err(
                            "data-type-mismatch",
                            format!(
                                "`{}` at `{}`: number must be finite",
                                self.display,
                                shown_ptr(ptr)
                            ),
                            *span,
                        );
                    }
                    Ok(Value::Number(*n))
                }
                Expr::Unary(UnOp::Neg, inner, span) => {
                    let Value::Number(n) = self.eval(inner, &Ty::Number, ptr)? else {
                        unreachable!()
                    };
                    if !(-n).is_finite() {
                        return err(
                            "data-type-mismatch",
                            format!(
                                "`{}` at `{}`: number must be finite",
                                self.display,
                                shown_ptr(ptr)
                            ),
                            *span,
                        );
                    }
                    Ok(Value::Number(-n))
                }
                _ => err(
                    "data-const-expr",
                    format!(
                        "`{}` at `{}`: expected a constant `number` literal",
                        self.display,
                        shown_ptr(ptr)
                    ),
                    expr.span(),
                ),
            },
            Ty::String => match expr {
                Expr::Str(s, span) => {
                    if s.len() > MAX_STRING_BYTES {
                        return err(
                            "data-too-large",
                            format!(
                                "`{}` at `{}`: string exceeds maximum length ({MAX_STRING_BYTES} bytes)",
                                self.display,
                                shown_ptr(ptr)
                            ),
                            *span,
                        );
                    }
                    Ok(Value::str(s))
                }
                _ => err(
                    "data-const-expr",
                    format!(
                        "`{}` at `{}`: expected a constant `string` literal",
                        self.display,
                        shown_ptr(ptr)
                    ),
                    expr.span(),
                ),
            },
            Ty::Bool => match expr {
                Expr::Bool(b, _) => Ok(Value::Bool(*b)),
                Expr::Unary(UnOp::Not, inner, _) => {
                    let Value::Bool(b) = self.eval(inner, &Ty::Bool, ptr)? else {
                        unreachable!()
                    };
                    Ok(Value::Bool(!b))
                }
                _ => err(
                    "data-const-expr",
                    format!(
                        "`{}` at `{}`: expected a constant `bool` literal",
                        self.display,
                        shown_ptr(ptr)
                    ),
                    expr.span(),
                ),
            },
            Ty::Enum(allowed) => match expr {
                Expr::Str(s, span) => {
                    if allowed.iter().any(|a| a == s) {
                        Ok(Value::str(s))
                    } else {
                        let choices = allowed
                            .iter()
                            .map(|a| format!("\"{a}\""))
                            .collect::<Vec<_>>()
                            .join(", ");
                        err(
                            "data-enum-value",
                            format!(
                                "`{}` at `{}`: invalid enum value \"{s}\"; expected one of {choices}",
                                self.display,
                                shown_ptr(ptr)
                            ),
                            *span,
                        )
                    }
                }
                _ => err(
                    "data-const-expr",
                    format!(
                        "`{}` at `{}`: expected a constant enum string literal",
                        self.display,
                        shown_ptr(ptr)
                    ),
                    expr.span(),
                ),
            },
            Ty::Id(_, carrier) => match (carrier, expr) {
                (IdCarrier::String, Expr::Str(s, _)) => Ok(Value::str(s)),
                (IdCarrier::Number, Expr::Number(n, _)) if n.is_finite() => Ok(Value::Number(*n)),
                _ => err(
                    "data-const-expr",
                    format!(
                        "`{}` at `{}`: expected a constant `{ty}` literal",
                        self.display,
                        shown_ptr(ptr)
                    ),
                    expr.span(),
                ),
            },
            Ty::Option(inner) => match expr {
                Expr::None(_) => Ok(Value::Option(None)),
                Expr::Some(arg, _) => Ok(Value::some(self.eval(arg, inner, ptr)?)),
                _ => err(
                    "data-const-expr",
                    format!(
                        "`{}` at `{}`: expected `none` or `some(...)` for `{ty}`",
                        self.display,
                        shown_ptr(ptr)
                    ),
                    expr.span(),
                ),
            },
            Ty::List(elem) => self.eval_list(expr, elem, None, ptr),
            Ty::BoundedList(elem, max) => self.eval_list(expr, elem, Some(*max), ptr),
            Ty::Record(shape_name) => self.eval_record(expr, shape_name, ptr),
            _ => err(
                "data-unsupported-type",
                format!(
                    "`{}` at `{}`: type `{ty}` is not supported in inline `data` constants",
                    self.display,
                    shown_ptr(ptr)
                ),
                expr.span(),
            ),
        }
    }

    fn eval_list(
        &mut self,
        expr: &contract_syntax::Expr,
        elem: &Ty,
        max: Option<u32>,
        ptr: &str,
    ) -> Result<Value, TypeError> {
        let contract_syntax::Expr::List(items, span) = expr else {
            return err(
                "data-const-expr",
                format!(
                    "`{}` at `{}`: expected a constant list literal `[...]`",
                    self.display,
                    shown_ptr(ptr)
                ),
                expr.span(),
            );
        };
        if let Some(limit) = max {
            if items.len() > limit as usize {
                return err(
                    "data-list-maximum",
                    format!(
                        "`{}` at `{}`: list has {} items, exceeding maximum `{limit}`",
                        self.display,
                        shown_ptr(ptr),
                        items.len()
                    ),
                    *span,
                );
            }
        }
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let child_ptr = format!("{ptr}/{i}");
            out.push(self.eval(item, elem, &child_ptr)?);
        }
        Ok(Value::list(out))
    }

    fn eval_record(
        &mut self,
        expr: &contract_syntax::Expr,
        shape_name: &str,
        ptr: &str,
    ) -> Result<Value, TypeError> {
        let contract_syntax::Expr::Call(shape, args, span) = expr else {
            return err(
                "data-const-expr",
                format!(
                    "`{}` at `{}`: expected a constant `{shape_name}(...)` record literal",
                    self.display,
                    shown_ptr(ptr)
                ),
                expr.span(),
            );
        };
        if shape != shape_name {
            return err(
                "data-type-mismatch",
                format!(
                    "`{}` at `{}`: expected `{shape_name}`, found `{shape}`",
                    self.display,
                    shown_ptr(ptr)
                ),
                *span,
            );
        }
        let Some(fields) = self.shapes.map.get(shape_name) else {
            return err(
                "data-unsupported-type",
                format!(
                    "`{}` at `{}`: unknown shape `{shape_name}`",
                    self.display,
                    shown_ptr(ptr)
                ),
                *span,
            );
        };
        let mut by_key: BTreeMap<&str, &contract_syntax::Expr> = BTreeMap::new();
        for arg in args {
            let contract_syntax::Expr::NamedArg(k, v, arg_span) = arg else {
                return err(
                    "data-const-expr",
                    format!(
                        "`{}` at `{}`: record literal `{shape_name}(...)` in `data` requires named field arguments",
                        self.display,
                        shown_ptr(ptr)
                    ),
                    arg.span(),
                );
            };
            if !fields.iter().any(|(fname, _)| fname == k) {
                let child_ptr = append_ptr(ptr, k);
                return err(
                    "data-unknown-field",
                    format!(
                        "`{}` at `{}`: unknown field `{k}` on `shape {shape_name}`",
                        self.display,
                        shown_ptr(&child_ptr)
                    ),
                    *arg_span,
                );
            }
            if by_key.insert(k.as_str(), v.as_ref()).is_some() {
                let child_ptr = append_ptr(ptr, k);
                return err(
                    "data-duplicate-key",
                    format!(
                        "`{}` at `{}`: duplicate field `{k}` on `shape {shape_name}`",
                        self.display,
                        shown_ptr(&child_ptr)
                    ),
                    *arg_span,
                );
            }
        }
        let mut out = Vec::with_capacity(fields.len());
        for (fname, fty) in fields {
            let child_ptr = append_ptr(ptr, fname);
            let val = match by_key.get(fname.as_str()) {
                Some(fexpr) => self.eval(fexpr, fty, &child_ptr)?,
                None => match fty {
                    Ty::Option(_) => Value::Option(None),
                    _ => {
                        return err(
                            "data-missing-field",
                            format!(
                                "`{}` at `{}`: missing required field `{fname}` (`{fty}`) on `shape {shape_name}`",
                                self.display,
                                shown_ptr(&child_ptr)
                            ),
                            *span,
                        );
                    }
                },
            };
            if let Some(r) = self.field_refinements.get(&(shape_name, fname.as_str())) {
                check_refinement_value(&val, &r.kind, &child_ptr, self.display, *span)?;
            }
            out.push(val);
        }
        Ok(Value::record(out))
    }
}

fn types_compatible(actual: &Ty, expected: &Ty) -> bool {
    match (actual, expected) {
        (Ty::BoundedList(a, _), Ty::List(b)) => types_compatible(a, b),
        (Ty::BoundedList(a, n), Ty::BoundedList(b, m)) => n <= m && types_compatible(a, b),
        (Ty::List(a), Ty::List(b)) => types_compatible(a, b),
        (Ty::Option(a), Ty::Option(b)) => types_compatible(a, b),
        _ => actual == expected,
    }
}
