//! Builds a plan row by row: string interning, code and data pools, and typed
//! row insertion returning validated ids.
//!
//! The compiler's lowering and the hand-built test plans both go through
//! this, so a plan is constructed in exactly one way and `Plan::validate`
//! is the one gate before encoding.

use crate::asm::Asm;
use crate::generated::*;
use crate::value::Value;
use crate::view::{build_view_from_upward, PlanView, SitePlacement};
use crate::{Bytes, Code, Plan, PlanError, Rows, StrId};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

mod declarations;
mod runtime;

/// One face of a declared family, as [`PlanBuilder::font_family`] takes it:
/// `@font-face`'s descriptors (LLP 1019 D2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face<'a> {
    /// App-relative TTF/OTF source.
    pub source: &'a str,
    /// CSS weights, low and high; one weight is both.
    pub weight: [u16; 2],
    /// Widths in tenths of a percent, low and high; `[1000, 1000]` is normal.
    pub stretch: [u16; 2],
    /// Italic, rather than normal.
    pub italic: bool,
}

/// A plan under construction.
#[derive(Debug, Default)]
pub struct PlanBuilder {
    plan: Plan,
    interned: HashMap<String, StrId, BuildHasherDefault<BodyHasher>>,
    /// Every code body appended so far, by content: an identical body is
    /// shared. Each reference is validated on its own (`check_code`), so a
    /// shared body is indistinguishable from a copy to every reader.
    bodies: HashMap<Vec<u8>, Code, BuildHasherDefault<BodyHasher>>,
    /// The design's values (`theme` rows' and slices'), interned at
    /// [`finish`](Self::finish) after bytecode strings, so a value-only edit
    /// keeps bytecode string ids stable. [`Plan::structure`] sorts the retained
    /// strings and remaps their references, including strings the app pass
    /// adds later (LLP 1121 stage 4).
    values: Vec<(ValueAt, String)>,
    /// Equal type rows in insertion order, including a resumed plan's duplicates.
    types_by: HashMap<TypeKey, Vec<TypesId>, BuildHasherDefault<BodyHasher>>,
    types_indexed: usize,
    /// In-memory upward placements synthesized into Format-7 `plan.view` on `finish`.
    node_sites: Vec<SitePlacement>,
    region_sites: Vec<(SitePlacement, Vec<ArmsId>)>,
    use_sites: Vec<SitePlacement>,
}

/// A `types` row's structure: what makes two rows equal.
type TypeKey = (TypeKind, Option<TypesId>, u32, u32, StrId, u32);

fn type_key(row: &TypesRow, maximum: u32) -> TypeKey {
    (
        row.kind,
        row.elem,
        row.fields.start,
        row.fields.len,
        row.name,
        maximum,
    )
}

/// Where a design value interned at finish goes.
#[derive(Debug)]
enum ValueAt {
    Theme(usize),
    Slice(usize),
}

/// A multiply-rotate hash for the pools' dedup tables: code bodies this
/// builder assembled and the plan's own strings, so no key is adversarial
/// and SipHash's cost buys nothing.
#[derive(Default)]
struct BodyHasher(u64);

impl Hasher for BodyHasher {
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.mix(u64::from_le_bytes(chunk.try_into().unwrap()));
        }
        let mut tail = [0u8; 8];
        tail[..chunks.remainder().len()].copy_from_slice(chunks.remainder());
        self.mix(u64::from_le_bytes(tail) ^ (bytes.len() as u64) << 56);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

impl BodyHasher {
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl PlanBuilder {
    /// Empty, with the identities every plan must carry.
    pub fn new(kernel_schema_digest: u64, _compiler_identity: u64) -> PlanBuilder {
        let mut builder = PlanBuilder {
            plan: Plan {
                kernel_schema_digest,
                ..Plan::default()
            },
            interned: HashMap::default(),
            bodies: HashMap::with_capacity_and_hasher(256, Default::default()),
            values: Vec::new(),
            types_by: HashMap::default(),
            types_indexed: 0,
            node_sites: Vec::new(),
            region_sites: Vec::new(),
            use_sites: Vec::new(),
        };
        // These eight distinct stack ids are part of the plan vocabulary.
        // A host may resolve several of them to one installed face; their
        // identities never collapse in the plan (LLP 1019 D3).
        for kind in [
            StackMemberKind::SystemUi,
            StackMemberKind::UiSansSerif,
            StackMemberKind::SansSerif,
            StackMemberKind::UiSerif,
            StackMemberKind::Serif,
            StackMemberKind::UiMonospace,
            StackMemberKind::Monospace,
            StackMemberKind::UiRounded,
        ] {
            builder.font_stack(&[(kind, None)]);
        }
        builder
    }

    /// Continue building from an existing plan (the bake rewrites resource data).
    pub fn from_plan(plan: Plan) -> PlanBuilder {
        let interned = plan
            .strings
            .iter()
            .enumerate()
            .map(|(i, s)| (s.to_owned(), StrId(i as u32)))
            .collect();
        let view = PlanView::new(&plan);
        let node_sites = (0..plan.nodes.len())
            .map(|i| {
                let id = NodesId(i as u32);
                SitePlacement {
                    parent: view.node_parent(id),
                    arm: view.node_arm(id),
                    order: view.node_order(id),
                }
            })
            .collect();
        let region_sites = (0..plan.regions.len())
            .map(|i| {
                let id = RegionsId(i as u32);
                (
                    SitePlacement {
                        parent: view.region_parent(id),
                        arm: view.region_arm(id),
                        order: view.region_order(id),
                    },
                    view.region_arms(id).to_vec(),
                )
            })
            .collect();
        let use_sites = (0..plan.component_uses.len())
            .map(|i| {
                let id = ComponentUsesId(i as u32);
                SitePlacement {
                    parent: view.component_use_parent(id),
                    arm: view.component_use_arm(id),
                    order: view.component_use_order(id),
                }
            })
            .collect();
        PlanBuilder {
            plan,
            interned,
            bodies: HashMap::default(),
            values: Vec::new(),
            types_by: HashMap::default(),
            types_indexed: 0,
            node_sites,
            region_sites,
            use_sites,
        }
    }

    /// Intern a string.
    pub fn str(&mut self, s: &str) -> StrId {
        if let Some(id) = self.interned.get(s) {
            return *id;
        }
        let id = StrId(self.plan.strings.len() as u32);
        self.plan.strings.push(s.to_string());
        self.interned.insert(s.to_string(), id);
        id
    }

    /// Append an assembled code body, or return the identical one already
    /// in the pool.
    pub fn code(&mut self, asm: Asm) -> Code {
        let bytes = asm.finish();
        if let Some(code) = self.bodies.get(&bytes) {
            return *code;
        }
        let code = Code {
            offset: self.plan.code.len() as u32,
            len: bytes.len() as u32,
        };
        self.plan.code.to_mut().extend_from_slice(&bytes);
        self.bodies.insert(bytes, code);
        code
    }

    /// A one-value code body: the value's literal, then `Return`.
    pub fn constant(&mut self, v: &Value) -> Code {
        let mut asm = Asm::new();
        self.push_literal(&mut asm, v);
        self.code(asm)
    }

    fn push_literal(&mut self, asm: &mut Asm, v: &Value) {
        match v {
            Value::Number(n) => {
                asm.number(*n);
            }
            Value::Int(i) => {
                asm.int(*i);
            }
            Value::Float(f) => {
                asm.number(if *f == 0.0 { 0.0 } else { *f });
            }
            Value::Bool(b) => {
                asm.bool(*b);
            }
            Value::HeapStr(_) | Value::InlineStr(_) => {
                let id = self.str(v.as_str().unwrap_or_default());
                asm.str(id);
            }
            Value::Unit => {
                asm.simple(Opcode::Unit);
            }
            Value::Option(None) => {
                asm.simple(Opcode::None);
            }
            Value::Option(Some(inner)) => {
                self.push_literal(asm, inner);
                asm.simple(Opcode::Some);
            }
            Value::List(items) => {
                for item in items.iter() {
                    self.push_literal(asm, item);
                }
                asm.list(items.len() as u32);
            }
            Value::Record(_) => panic!("a record literal needs its type; use Asm::record"),
        }
    }

    /// Append a value to the data pool.
    pub fn data(&mut self, v: &Value) -> Bytes {
        let bytes = v.to_bytes();
        let offset = self.plan.data.len() as u32;
        self.plan.data.to_mut().extend_from_slice(&bytes);
        Bytes {
            offset,
            len: bytes.len() as u32,
        }
    }

    /// An empty data reference.
    pub fn no_data(&self) -> Bytes {
        Bytes {
            offset: self.plan.data.len() as u32,
            len: 0,
        }
    }

    /// A primitive type row.
    pub fn primitive(&mut self, kind: TypeKind) -> TypesId {
        assert!(matches!(
            kind,
            TypeKind::Number
                | TypeKind::Int
                | TypeKind::Float
                | TypeKind::Bool
                | TypeKind::String
                | TypeKind::Unit
        ));
        let name = self.str(kind.name());
        self.push_type(TypesRow {
            kind,
            elem: None,
            fields: FieldsRange::default(),
            name,
        })
    }

    /// A string restricted to these finite members. String rows with fields
    /// carry the members as field names (each field has the primitive string type).
    pub fn string_enum(&mut self, values: &[String]) -> TypesId {
        let string = self.primitive(TypeKind::String);
        let fields: Vec<_> = values.iter().map(|v| (v.as_str(), string)).collect();
        let id = self.record("enum", &fields);
        let before = type_key(&self.plan.types[id.0 as usize], 0);
        self.plan.types[id.0 as usize].kind = TypeKind::String;
        self.retyped(id, before);
        id
    }

    /// `Option<elem>`.
    pub fn option(&mut self, elem: TypesId) -> TypesId {
        let name = self.str("option");
        self.push_type(TypesRow {
            kind: TypeKind::Option,
            elem: Some(elem),
            fields: FieldsRange::default(),
            name,
        })
    }

    /// `List<elem>`.
    pub fn list(&mut self, elem: TypesId) -> TypesId {
        self.list_with_maximum(elem, None)
    }

    /// A list of at most `maximum` elements when a maximum is supplied.
    pub fn list_with_maximum(
        &mut self,
        elem: TypesId,
        maximum: Option<std::num::NonZeroU32>,
    ) -> TypesId {
        let name = self.str("list");
        self.push_type_with_maximum(
            TypesRow {
                kind: TypeKind::List,
                elem: Some(elem),
                fields: FieldsRange::default(),
                name,
            },
            maximum.map_or(0, std::num::NonZeroU32::get),
        )
    }

    /// A record type with named fields in order.
    pub fn record(&mut self, name: &str, fields: &[(&str, TypesId)]) -> TypesId {
        let start = self.plan.fields.len() as u32;
        for (fname, ty) in fields {
            let name = self.str(fname);
            self.plan.fields.push(FieldsRow { name, ty: *ty });
        }
        let name = self.str(name);
        self.push_type(TypesRow {
            kind: TypeKind::Record,
            elem: None,
            fields: FieldsRange {
                start,
                len: fields.len() as u32,
            },
            name,
        })
    }

    fn push_type(&mut self, row: TypesRow) -> TypesId {
        self.push_type_with_maximum(row, 0)
    }

    fn push_type_with_maximum(&mut self, row: TypesRow, maximum: u32) -> TypesId {
        // Structural interning keeps equal types equal by id, which is what
        // `Record` opcodes and `conforms` compare against.
        self.index_types();
        if let Some(rows) = self.types_by.get(&type_key(&row, maximum)) {
            return rows[0];
        }
        let id = TypesId(self.plan.types.len() as u32);
        self.plan.types.push(row);
        if maximum != 0 {
            self.plan
                .list_maxima
                .push(ListMaximaRow { ty: id, maximum });
        }
        self.index_types();
        id
    }

    /// Index the `types` rows not indexed yet, each under its structure.
    fn index_types(&mut self) {
        for i in self.types_indexed..self.plan.types.len() {
            let maximum = self
                .plan
                .list_maximum(TypesId(i as u32))
                .map_or(0, core::num::NonZeroU32::get);
            let key = type_key(&self.plan.types[i], maximum);
            self.types_by
                .entry(key)
                .or_default()
                .push(TypesId(i as u32));
        }
        self.types_indexed = self.plan.types.len();
    }

    /// An enum changes kind after insertion; keep the earliest equal row first.
    fn retyped(&mut self, id: TypesId, before: TypeKey) {
        if let Some(rows) = self.types_by.get_mut(&before) {
            rows.retain(|row| *row != id);
            if rows.is_empty() {
                self.types_by.remove(&before);
            }
        }
        let after = type_key(&self.plan.types[id.0 as usize], 0);
        let rows = self.types_by.entry(after).or_default();
        let at = rows.partition_point(|row| row.0 < id.0);
        rows.insert(at, id);
    }

    /// Enclosing arm recorded for `node` so far while building.
    pub fn node_arm(&self, node: NodesId) -> Option<ArmsId> {
        self.node_sites.get(node.0 as usize).and_then(|s| s.arm)
    }

    /// Arms recorded for `region` so far while building.
    pub fn region_arms(&self, region: RegionsId) -> &[ArmsId] {
        self.region_sites
            .get(region.0 as usize)
            .map_or(&[], |(_, arms)| arms.as_slice())
    }

    /// Frames removed when a reader inside `reader` calls a row owned by enclosing `owner`,
    /// resolved against in-memory placements prior to [`finish`](Self::finish).
    pub fn frame_cut(&self, mut reader: Option<ArmsId>, owner: Option<ArmsId>) -> Option<u32> {
        let mut cut = 0;
        while reader != owner {
            let r = self.plan.arm(reader?).region;
            reader = self.region_sites.get(r.0 as usize)?.0.arm;
            cut += 1;
        }
        Some(cut)
    }

    /// The plan, validated.
    pub fn finish(mut self) -> Result<Plan, PlanError> {
        for (at, text) in std::mem::take(&mut self.values) {
            let id = self.str(&text);
            match at {
                ValueAt::Theme(i) => self.plan.theme[i].value = id,
                ValueAt::Slice(i) => self.plan.theme_slices[i].value = id,
            }
        }
        self.plan.view = Rows::from(build_view_from_upward(
            &self.node_sites,
            &self.region_sites,
            &self.use_sites,
        ));
        self.plan.validate()?;
        Ok(self.plan)
    }

    /// Read access while building.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }
}
